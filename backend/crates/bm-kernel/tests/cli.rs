use serde_json::Value;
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
fn a_workspace_goes_from_new_to_status_to_settings() {
    let root = tempfile::tempdir().unwrap();

    let out = bm(root.path(), &["ws", "new", "mybook"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "mybook");

    let out = bm(root.path(), &["ws", "new", "mybook"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("already exists"));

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
    assert_eq!(json(&out)["output"], serde_json::json!(10));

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
