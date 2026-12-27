use bm_kernel::{Book, ChapterId, CrawlResult, Node, NodeId, NodeKind, StepId, Unit, Workspace};
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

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

/// A root with the core script package; the workspace is made by the test.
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
    root
}

/// Puts a chapter in the book `net` the way `crawl.extract` will.
fn seed(root: &Path, url: &str, title: &str, text: &str) {
    let mut ws = Workspace::open(root, "net").unwrap();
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

#[test]
fn a_job_runs_on_a_worker_through_the_command_line() {
    let root = box_with_core();
    let config = root.path().join("config.json");
    std::fs::write(&config, "{}").unwrap();
    let out = bm(
        root.path(),
        &["create", "net", "--config", &config.to_string_lossy()],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "net");
    seed(root.path(), "https://net/1", "One", "One. . .");
    seed(root.path(), "https://net/2", "Two", "Two.");

    let mut run = Command::new(env!("CARGO_BIN_EXE_bm"))
        .args([
            "run",
            "net",
            "--until",
            "crawl.clean",
            "--listen",
            "127.0.0.1:0",
            "--wait",
            "30",
        ])
        .arg("--root")
        .arg(root.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let address = {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Ok(text) = std::fs::read_to_string(root.path().join("conductor.json")) {
                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                    if let Some(address) = value.get("address").and_then(Value::as_str) {
                        break address.to_owned();
                    }
                }
            }
            if let Ok(Some(status)) = run.try_wait() {
                panic!("the run ended before it listened: {status}");
            }
            assert!(Instant::now() < deadline, "waited 30 s for conductor.json");
            std::thread::sleep(Duration::from_millis(10));
        }
    };

    let worker = Command::new(env!("CARGO_BIN_EXE_bm"))
        .args(["worker", "--at", &address, "--name", "cli", "--secret-file"])
        .arg(root.path().join("join-secret"))
        .arg("--cache")
        .arg(root.path().join("cache"))
        .args(["--once", "--root"])
        .arg(root.path())
        .output()
        .unwrap();
    let run = run.wait_with_output().unwrap();

    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let went = json(&run);
    assert_eq!(went["summary"], json!("2 chapters: 2 ran, 0 failed"));
    assert_eq!(went["output"]["workers"]["cli"], json!(2));
    assert!(
        worker.status.success(),
        "{}",
        String::from_utf8_lossy(&worker.stderr)
    );
    assert!(
        String::from_utf8_lossy(&worker.stdout).contains("joined as cli"),
        "{}",
        String::from_utf8_lossy(&worker.stdout)
    );
}
