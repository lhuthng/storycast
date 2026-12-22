use bm_kernel::{Book, ChapterId, CrawlResult, Node, NodeId, NodeKind, StepId, Unit, Workspace};
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Output};

fn bm(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bm"))
        .args(args)
        .arg("--root")
        .arg(root)
        .output()
        .unwrap()
}

fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn a_workspace_goes_from_create_to_status_to_settings() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config.json");
    std::fs::write(
        &config,
        r#"{
  "book": { "title": "My Book" },
  "digest": { "progress_chapters": 25 }
}"#,
    )
    .unwrap();
    let config_arg = config.to_string_lossy().into_owned();

    let out = bm(root.path(), &["create", "mybook", "--config", &config_arg]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "mybook");

    let out = bm(root.path(), &["create", "mybook", "--config", &config_arg]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("already exists"));

    let missing = root.path().join("missing.json");
    let out = bm(
        root.path(),
        &["create", "other", "--config", &missing.to_string_lossy()],
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("reading"));

    let bad = root.path().join("bad.json");
    std::fs::write(&bad, "{not json").unwrap();
    let out = bm(
        root.path(),
        &["create", "other", "--config", &bad.to_string_lossy()],
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not valid JSON"));

    let list = root.path().join("list.json");
    std::fs::write(&list, "[]").unwrap();
    let out = bm(
        root.path(),
        &["create", "other", "--config", &list.to_string_lossy()],
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("JSON object"));

    let out = bm(root.path(), &["ws", "ls"]);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "mybook");

    let out = bm(root.path(), &["status", "mybook"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let status = json(&out);
    assert_eq!(status["output"]["name"], serde_json::json!("mybook"));
    assert_eq!(status["output"]["chapters"], serde_json::json!(0));
    assert_eq!(status["class"], serde_json::json!("read"));

    let out = bm(
        root.path(),
        &["settings", "get", "mybook", "digest.progress_chapters"],
    );
    assert_eq!(json(&out)["output"], serde_json::json!(25));
    let out = bm(root.path(), &["settings", "get", "mybook", "book.title"]);
    assert_eq!(json(&out)["output"], serde_json::json!("My Book"));
    let out = bm(
        root.path(),
        &["settings", "get", "mybook", "language.source"],
    );
    assert_eq!(json(&out)["output"], serde_json::json!("auto"));

    let out = bm(
        root.path(),
        &["settings", "set", "mybook", "language.target", "vi-VN"],
    );
    assert!(out.status.success());
    assert_eq!(json(&out)["output"]["changed"], serde_json::json!(true));
    let out = bm(
        root.path(),
        &["settings", "get", "mybook", "language.target"],
    );
    assert_eq!(json(&out)["output"], serde_json::json!("vi-VN"));

    let out = bm(
        root.path(),
        &[
            "settings",
            "set",
            "mybook",
            "language.target",
            "en-US",
            "--dry-run",
        ],
    );
    assert_eq!(json(&out)["dry_run"], serde_json::json!(true));
    let out = bm(
        root.path(),
        &["settings", "get", "mybook", "language.target"],
    );
    assert_eq!(json(&out)["output"], serde_json::json!("vi-VN"));

    let out = bm(
        root.path(),
        &[
            "settings",
            "set",
            "mybook",
            "digest.progress_chapters",
            "25",
        ],
    );
    assert!(out.status.success());
    let out = bm(
        root.path(),
        &["settings", "get", "mybook", "digest.progress_chapters"],
    );
    assert_eq!(json(&out)["output"], serde_json::json!(25));

    let out = bm(root.path(), &["status", "nothing"]);
    assert!(!out.status.success());
}

/// A root with the core script package and a workspace named `mybook`.
fn box_with_core() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let core = root
        .path()
        .join("library")
        .join("scripts")
        .join("core")
        .join("1.0.0")
        .join("functions");
    std::fs::create_dir_all(&core).unwrap();
    let clean = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../library/scripts/core/1.0.0/functions/clean.lua");
    std::fs::copy(clean, core.join("clean.lua")).unwrap();
    let config = root.path().join("config.json");
    std::fs::write(&config, "{}").unwrap();
    let out = bm(
        root.path(),
        &["create", "mybook", "--config", &config.to_string_lossy()],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    root
}

/// Puts a chapter in the book the way `crawl.extract` will.
fn seed(root: &Path, url: &str, title: &str, text: &str) {
    let mut ws = Workspace::open(root, "mybook").unwrap();
    let id = ChapterId::from_url(url);
    let mut book: Book = ws.get(&Unit::Book, None).unwrap().unwrap();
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
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_run_cleans_the_book_and_says_so_in_its_exit_code() {
    let root = box_with_core();
    let run = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_bm"));
        command.args(args).arg("--root").arg(root.path());
        command.output().unwrap()
    };

    // An empty book plans nothing and runs nothing.
    let out = run(&["run", "mybook", "--plan"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let plan = json(&out);
    assert_eq!(plan["class"], json!("run"));
    assert_eq!(plan["dry_run"], json!(true));
    assert_eq!(plan["summary"], json!("0 chapters, 0 jobs: no jobs"));
    assert_eq!(plan["output"]["jobs"], json!([]));
    let out = run(&["run", "mybook"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(json(&out)["summary"], json!("0 chapters: 0 ran, 0 failed"));

    // Two chapters; the gate refuses the second.
    seed(root.path(), "https://e.com/1", "One", "One. . .");
    seed(root.path(), "https://e.com/2", "Two", "Two.");
    let functions = root
        .path()
        .join("workspaces")
        .join("mybook")
        .join("functions");
    std::fs::write(
        functions.join("gate.lua"),
        r#"return { point = "crawl.clean.gate", gate = function(ctx, output)
  if output.title == "Two" then return { action = "exit", code = "bad_title", why = "Two is not a title" } end
  return { action = "next" }
end }"#,
    )
    .unwrap();

    let out = run(&["run", "mybook", "--plan", "--until", "crawl.clean"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let plan = json(&out);
    assert_eq!(
        plan["summary"],
        json!("2 chapters, 6 jobs: 2 missing, 4 unavailable")
    );
    assert_eq!(plan["output"]["jobs"][0]["state"], json!("missing"));
    assert_eq!(plan["output"]["jobs"].as_array().unwrap().len(), 2);

    let out = run(&["fn", "ls", "mybook"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let listed = json(&out);
    assert_eq!(
        listed["output"]["packages"],
        json!([{ "name": "core", "version": "1.0.0" }])
    );
    assert_eq!(
        listed["output"]["scripts"],
        json!([
            { "id": "core/clean", "step": "crawl.clean", "hooks": [], "scope": "chapter" },
            { "id": "workspace/gate", "step": "crawl.clean", "hooks": ["gate"], "scope": "chapter" }
        ])
    );
    let out = run(&["fn", "chain", "mybook", "crawl.clean.gate"]);
    assert_eq!(
        json(&out)["output"]["chain"][0]["id"],
        json!("workspace/gate")
    );

    let out = run(&["run", "mybook"]);
    assert_eq!(out.status.code(), Some(1), "a failed chapter fails the run");
    let went = json(&out);
    assert_eq!(went["summary"], json!("2 chapters: 1 ran, 1 failed"));
    assert_eq!(went["output"]["failed"][0]["code"], json!("bad_title"));

    let out = run(&["show", "mybook", "1", "SourceText"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(json(&out)["output"]["paragraphs"], json!(["One…"]));
    let out = run(&["show", "mybook", "2", "SourceText"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("no SourceText for chapter 2"));

    // What does not load names what to fix.
    let out = Command::new(env!("CARGO_BIN_EXE_bm"))
        .args(["run", "mybook", "--plan"])
        .arg("--library")
        .arg(root.path().join("nowhere"))
        .arg("--root")
        .arg(root.path())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("no script package \"core\""),
        "{}",
        stderr(&out)
    );
    let out = run(&["fn", "chain", "mybook", "bogus"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("a point is written stage.step.hook"));
    let out = run(&["run", "nothing", "--plan"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("no workspace at"));
    let out = run(&["run", "mybook", "--plan", "--first", "9"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("no chapter"));
}
